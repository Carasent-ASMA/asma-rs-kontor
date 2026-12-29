//! One resolution rule: explicit flag, then `KONTOR_CONFIG_DIR`, then the
//! verified private project registration.
//!
//! There is no fallback to the working directory, another project, a legacy
//! ASMA pointer or a saved snapshot. Relative explicit inputs resolve once
//! against the invocation directory.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::identity::{ProjectIdentity, project_identity};
use crate::registration::{Registration, read_registration};

/// No explicit selection and no usable registered folder.
pub const UNREGISTERED: &str = "no registered project config folder: pass --config-dir, set KONTOR_CONFIG_DIR, or register one with `kontor fleet bind`";

/// How the selected folder was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The explicit `--config-dir` flag.
    Flag,
    /// The `KONTOR_CONFIG_DIR` environment variable.
    Environment,
    /// One verified private project registration record.
    Registered,
}

impl Origin {
    /// The stable machine spelling used by the read-only JSON interface.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Environment => "environment",
            Self::Registered => "registered",
        }
    }
}

/// One resolved configuration folder and its verified provenance.
#[derive(Debug, Clone)]
pub struct Selection {
    /// The canonical absolute configuration folder.
    pub root: PathBuf,
    /// Which precedence step selected it.
    pub origin: Origin,
    /// The verified private registration, when selected through the registry.
    pub registration: Option<Registration>,
    /// The project identity for a registered folder; explicit selections
    /// leave entry validation to their consumer or to `verify_project`.
    pub project: Option<ProjectIdentity>,
}

/// Resolve with process environment and the current working directory.
///
/// # Errors
/// Returns one short diagnostic naming the problem and only the path that helps.
pub fn resolve_process(flag: Option<&Path>) -> Result<Selection, String> {
    let cwd = std::env::current_dir()
        .ok()
        .map(|path| path.canonicalize().unwrap_or(path));
    resolve_with(|name| std::env::var_os(name), flag, cwd.as_deref())
}

/// Resolve against an injected environment lookup and invocation directory.
///
/// `lookup` is called only for `KONTOR_CONFIG_DIR`, `XDG_STATE_HOME` and
/// `HOME`, and only when the earlier precedence step did not select a folder.
/// The legacy ASMA pointer is never read.
///
/// # Errors
/// Returns one short diagnostic naming the problem and only the path that helps.
pub fn resolve_with(
    lookup: impl Fn(&str) -> Option<OsString>,
    flag: Option<&Path>,
    cwd: Option<&Path>,
) -> Result<Selection, String> {
    let expand = |path: &Path| -> Result<PathBuf, String> {
        if path.as_os_str().is_empty() {
            return Err("--config-dir requires a folder".into());
        }
        let leading: PathBuf = path
            .components()
            .skip_while(|part| matches!(part, Component::CurDir))
            .collect();
        if let Some(Component::Normal(first)) = leading.components().next()
            && first.as_encoded_bytes().starts_with(b"~")
        {
            if first.as_encoded_bytes() != b"~" {
                return Err("Only ~ and ~/... home expansion is supported.".into());
            }
            let tail = leading
                .strip_prefix("~")
                .map_err(|_| "Only ~ and ~/... home expansion is supported.".to_owned())?;
            return lookup("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())
                .map(|home| home.join(tail))
                .ok_or_else(|| "HOME must be an absolute path".into());
        }
        Ok(path.to_path_buf())
    };
    if let Some(path) = flag {
        return Ok(Selection {
            root: explicit_root(&expand(path)?, cwd)?,
            origin: Origin::Flag,
            registration: None,
            project: None,
        });
    }
    if let Some(value) = lookup("KONTOR_CONFIG_DIR") {
        let value = value
            .to_str()
            .ok_or("KONTOR_CONFIG_DIR is not valid UTF-8")?
            .trim();
        if value.is_empty() {
            return registered_config(&lookup, cwd);
        }
        let path = expand(Path::new(value))?;
        return Ok(Selection {
            root: explicit_root(&path, cwd)?,
            origin: Origin::Environment,
            registration: None,
            project: None,
        });
    }
    registered_config(&lookup, cwd)
}

/// Resolve a selected folder's project identity for JSON/protocol consumers.
///
/// # Errors
/// Returns the selected entry's validation diagnostic.
pub fn verify_project(root: &Path) -> Result<ProjectIdentity, String> {
    project_identity(root)
}

fn explicit_root(selected: &Path, cwd: Option<&Path>) -> Result<PathBuf, String> {
    let candidate = if selected.is_absolute() {
        selected.to_path_buf()
    } else if let Some(cwd) = cwd {
        cwd.join(selected)
    } else {
        return Err("selected config folder does not exist or cannot be read".to_owned());
    };
    // Drop trailing slash and dot without folding parent traversal across links.
    let candidate: PathBuf = candidate.components().collect();
    if candidate.is_symlink() {
        return Err(format!(
            "selected config folder is a link: {}",
            candidate.display()
        ));
    }
    let root = candidate
        .canonicalize()
        .map_err(|_| "selected config folder does not exist or cannot be read".to_owned())?;
    if !root.is_dir() {
        return Err("selected config folder is not a directory".to_owned());
    }
    physical_root(root)
}

/// Use the filesystem's spelling for both current and older registrations.
/// macOS canonicalize can retain a second name under /System/Volumes/Data.
#[cfg(target_os = "macos")]
fn physical_root(root: PathBuf) -> Result<PathBuf, String> {
    macos_directory(root, false)
}

#[cfg(target_os = "macos")]
fn macos_directory(root: PathBuf, working_directory: bool) -> Result<PathBuf, String> {
    use rustix::fs::{Mode, OFlags, getpath, open};
    use std::os::unix::{ffi::OsStringExt, fs::MetadataExt};

    let problem = || format!("cannot verify physical directory: {}", root.display());
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let dir = match open(&root, flags, Mode::empty()) {
        Ok(fd) => fs::File::from(fd),
        // The invocation directory only establishes workspace membership.
        // A searchable directory need not be listable. Keep config roots strict.
        Err(rustix::io::Errno::ACCESS) if working_directory => return Ok(unavailable_scope(root)),
        Err(_) => return Err(problem()),
    };
    let name = getpath(&dir).map_err(|_| problem())?;
    let path = PathBuf::from(OsString::from_vec(name.into_bytes()));
    let held = dir.metadata().map_err(|_| problem())?;
    let actual = fs::symlink_metadata(&path).map_err(|_| problem())?;
    if !actual.is_dir() || (held.dev(), held.ino()) != (actual.dev(), actual.ino()) {
        return Err(problem());
    }
    Ok(path)
}

#[cfg(not(target_os = "macos"))]
fn physical_root(root: PathBuf) -> Result<PathBuf, String> {
    Ok(root)
}

/// The default state root from the current process environment.
///
/// # Errors
/// Refuses a relative `XDG_STATE_HOME` or a missing, empty or relative `HOME`
/// by name.
pub fn default_state_root() -> Result<Option<PathBuf>, String> {
    state_root_from(&|name| std::env::var_os(name))
}

fn state_root_from(lookup: &impl Fn(&str) -> Option<OsString>) -> Result<Option<PathBuf>, String> {
    if let Some(value) = lookup("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(value);
        if !root.is_absolute() {
            return Err("XDG_STATE_HOME must be an absolute path".to_owned());
        }
        return Ok(Some(root));
    }
    let Some(home) = lookup("HOME").filter(|value| !value.is_empty()) else {
        return Err("HOME must be an absolute path".to_owned());
    };
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        return Err("HOME must be an absolute path".to_owned());
    }
    Ok(Some(home.join(".local/state")))
}

struct Candidate {
    root: PathBuf,
    registration: Registration,
    identity: ProjectIdentity,
}

fn registered_config(
    lookup: &impl Fn(&str) -> Option<OsString>,
    cwd: Option<&Path>,
) -> Result<Selection, String> {
    let Some(state) = state_root_from(lookup)? else {
        return Err(UNREGISTERED.to_owned());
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
            return Err(UNREGISTERED.to_owned());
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
        let entry = entry.map_err(|_| "cannot enumerate project registrations".to_owned())?;
        let file_type = entry
            .file_type()
            .map_err(|_| "cannot inspect project registration".to_owned())?;
        if file_type.is_symlink() {
            return Err(format!(
                "linked project registration: {}",
                entry.path().display()
            ));
        }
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
    let mut candidates = BTreeMap::new();
    let mut missing = Vec::new();
    let mut tracked = Vec::new();
    let mut changed = Vec::new();
    let mut misplaced = Vec::new();
    for record in records {
        let registration = read_registration(&record)?;
        let in_identity_directory = record
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            == Some(registration.project.as_str());
        if !in_identity_directory {
            let scope = registered_root(&registration.config_dir)
                .unwrap_or_else(|_| unavailable_scope(registration.config_dir.clone()));
            misplaced.push((scope.clone(), record));
            changed.push(scope);
            continue;
        }
        if registration.source != "local" {
            let path = registration.config_dir;
            // An unusable tracked source reserves its original location.
            // It must neither become a default nor disable an unrelated one.
            tracked.push(registered_root(&path).unwrap_or_else(|_| unavailable_scope(path)));
            continue;
        }
        match verified_folder(registration)? {
            VerifiedFolder::Missing(folder) => missing.push(unavailable_scope(folder)),
            VerifiedFolder::Changed(folder) => changed.push(folder),
            VerifiedFolder::Good(candidate) => {
                candidates
                    .entry(candidate.root.clone())
                    .or_insert(candidate);
            }
        }
    }
    // A folder with contradictory owners cannot be chosen even when
    // one of the records still matches its current entry.
    for folder in changed.iter().chain(&tracked) {
        candidates.remove(folder);
    }
    if candidates.is_empty() {
        if let Some((_, record)) = misplaced.first() {
            return Err(format!(
                "project record folder does not match the selected project identity: {}",
                record.display()
            ));
        }
        if let Some(folder) = changed.first() {
            return Err(format!(
                "project record does not match the selected project: {}",
                folder.display()
            ));
        }
        if !missing.is_empty() {
            let list = missing
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "registered project config folder is missing: {list}"
            ));
        }
        return Err(UNREGISTERED.to_owned());
    }
    missing.extend(tracked);
    missing.extend(changed);
    let choices: Vec<&Candidate> = candidates.values().collect();
    // An offline registration still owns its scope. With more than one
    // registration, demand positive workspace evidence even for the last survivor.
    if choices.len() == 1 && missing.is_empty() {
        let candidate = choices[0];
        return Ok(Selection {
            root: candidate.root.clone(),
            origin: Origin::Registered,
            registration: Some(candidate.registration.clone()),
            project: Some(candidate.identity.clone()),
        });
    }
    let unavailable = |message: String| {
        if missing.is_empty() {
            return message;
        }
        let paths = missing
            .iter()
            .map(|folder| folder.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        format!("{message}. Unavailable or tracked: {paths}")
    };
    let chosen = choose_registered(cwd, &choices).map_err(unavailable)?;
    // An unavailable config can sit several levels below its catalog.
    if let Some(root) = project_root(chosen)
        && missing
            .iter()
            .any(|path| path != &chosen.root && path.starts_with(&root))
    {
        return Err(unavailable(
            "a matching project is unavailable; choose one with --config-dir".into(),
        ));
    }
    Ok(Selection {
        root: chosen.root.clone(),
        origin: Origin::Registered,
        registration: Some(chosen.registration.clone()),
        project: Some(chosen.identity.clone()),
    })
}

enum VerifiedFolder {
    Missing(PathBuf),
    Changed(PathBuf),
    Good(Candidate),
}

// A missing child still belongs to the physical workspace above it.
fn unavailable_scope(folder: PathBuf) -> PathBuf {
    #[cfg(target_os = "macos")]
    for parent in folder.ancestors().skip(1) {
        if let Ok(root) = registered_root(parent)
            && let Ok(rest) = folder.strip_prefix(parent)
        {
            return root.join(rest);
        }
    }
    folder
}

fn registered_root(folder: &Path) -> Result<PathBuf, String> {
    let root = folder.canonicalize().map_err(|_| {
        format!(
            "registered project config folder cannot be read: {}",
            folder.display()
        )
    })?;
    // macOS resolves case, normalization and volume aliases even when
    // there are no links. Never accept an alias through a symlink.
    if root != folder
        && (!cfg!(target_os = "macos")
            || folder
                .ancestors()
                .any(|part| fs::symlink_metadata(part).map_or(true, |info| info.is_symlink())))
    {
        return Err(format!(
            "registered project config folder does not match its recorded path: {}",
            folder.display()
        ));
    }
    physical_root(root)
}

fn verified_folder(registration: Registration) -> Result<VerifiedFolder, String> {
    let folder = registration.config_dir.clone();
    let metadata = match fs::symlink_metadata(&folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(VerifiedFolder::Missing(folder));
        }
        Err(_) => {
            return Err(format!(
                "registered project config folder cannot be read: {}",
                folder.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "registered project config folder is a link: {}",
            folder.display()
        ));
    }
    if !metadata.is_dir() {
        return Err(format!(
            "registered project config folder is not a directory: {}",
            folder.display()
        ));
    }
    let root = registered_root(&folder)?;
    let identity = project_identity(&root).map_err(|problem| {
        format!(
            "registered project config folder cannot be verified: {}: {problem}",
            root.display()
        )
    })?;
    if identity.identity != registration.project {
        return Ok(VerifiedFolder::Changed(root));
    }
    Ok(VerifiedFolder::Good(Candidate {
        root,
        registration,
        identity,
    }))
}

fn project_root(candidate: &Candidate) -> Option<PathBuf> {
    let catalog = candidate.identity.repository_catalog.as_deref()?;
    crate::identity::workspace_root_upward(&candidate.root, catalog)
}

fn choice_list(choices: &[&Candidate]) -> String {
    choices
        .iter()
        .map(|choice| choice.root.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn choose_registered<'a>(
    cwd: Option<&Path>,
    choices: &[&'a Candidate],
) -> Result<&'a Candidate, String> {
    let list = choice_list(choices);
    let Some(cwd) = cwd.and_then(|path| path.canonicalize().ok()) else {
        return Err(format!(
            "several project config folders are registered; choose one with --config-dir: {list}"
        ));
    };
    #[cfg(target_os = "macos")]
    let cwd = macos_directory(cwd, true)?;
    let mut matches = Vec::new();
    for candidate in choices {
        let Some(root) = project_root(candidate) else {
            continue;
        };
        if cwd.starts_with(&root) {
            matches.push((root.components().count(), *candidate));
        }
    }
    if matches.is_empty() {
        return Err(format!(
            "no registered project config folder contains {}; choose one with --config-dir: {list}",
            cwd.display()
        ));
    }
    let deepest = matches
        .iter()
        .map(|(depth, _)| *depth)
        .max()
        .unwrap_or_default();
    let best: Vec<&Candidate> = matches
        .into_iter()
        .filter(|(depth, _)| *depth == deepest)
        .map(|(_, candidate)| candidate)
        .collect();
    match best.as_slice() {
        [only] => Ok(*only),
        _ => Err(format!(
            "several registered project config folders contain {}; choose one with --config-dir: {list}",
            cwd.display()
        )),
    }
}
