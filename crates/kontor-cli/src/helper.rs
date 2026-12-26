//! Helper programs named `kontor-NAME` found on `PATH`.
//!
//! A helper is only considered when no real `kontor` command or group has the
//! same name. The lookup validates the name shape, searches all of `PATH`,
//! skips the current folder and refuses a non-executable or ambiguous helper.
//! A non-executable `kontor-NAME` anywhere on `PATH` blocks the helper even
//! when an executable copy exists elsewhere. The helper runs directly, without
//! a shell, with the arguments after `NAME` unchanged and its standard streams
//! and environment inherited.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::Metadata;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use crate::output::{self, ExitClass};

const PREFIX: &str = "kontor-";

/// One lowercase, PATH-safe helper name.
pub(crate) fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

fn program_name(name: &str) -> String {
    format!("{PREFIX}{name}")
}

/// Handle a raw invocation before clap parses it.
///
/// Returns `None` when the invocation belongs to today's `kontor` behavior:
/// a real command or group, `help`, no name, an option-looking word, or no
/// helper program on `PATH`.
pub(crate) fn dispatch_request() -> Option<ExitCode> {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut index = 0;
    while index < arguments.len() {
        let argument = arguments[index].to_str()?;
        match argument {
            "--tier" | "--state-root" | "--base-url" => index += 2,
            _ if ["--tier=", "--state-root=", "--base-url="]
                .iter()
                .any(|prefix| argument.starts_with(prefix)) =>
            {
                index += 1;
            }
            "-h" | "--help" | "--version" => return None,
            _ if argument.starts_with('-') => return None,
            "help" => return None,
            name => {
                if !valid_name(name) || crate::commands::has_command(name) {
                    return None;
                }
                return match find(name) {
                    Ok(Some(path)) => {
                        if let Err(problem) = crate::cli_env::load_for_helper() {
                            output::note(problem);
                            return Some(ExitCode::from(ExitClass::Local.code()));
                        }
                        Some(run(name, &path, &arguments[index + 1..]))
                    }
                    Ok(None) => None,
                    Err(problem) => {
                        output::note(problem);
                        Some(ExitCode::from(ExitClass::Local.code()))
                    }
                };
            }
        }
    }
    None
}

/// Find one helper executable on `PATH`, or explain why it cannot run.
fn find(name: &str) -> Result<Option<PathBuf>, String> {
    let program = program_name(name);
    let mut chosen: Option<(PathBuf, FileIdentity)> = None;
    for directory in search_directories() {
        let candidate = directory.join(&program);
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            continue;
        };
        // `metadata` follows symlinks, so a symlink to a directory is skipped
        // together with a directory of that name. Anything else that is not a
        // regular file is skipped as well.
        if metadata.is_dir() || !metadata.is_file() {
            continue;
        }
        if !is_executable(&metadata) {
            return Err(format!(
                "helper `{program}` at {} is not executable",
                candidate.display()
            ));
        }
        let identity = FileIdentity::of(&metadata);
        match &chosen {
            None => chosen = Some((candidate, identity)),
            Some((first, first_identity)) if *first_identity == identity => {}
            Some((first, _)) => {
                return Err(format!(
                    "helper `{program}` is ambiguous: {} and {}",
                    first.display(),
                    candidate.display()
                ));
            }
        }
    }
    Ok(chosen.map(|(path, _)| path))
}

/// The helper names found as executable `kontor-NAME` files on `PATH`.
pub(crate) fn names_on_path() -> Vec<String> {
    let mut names = BTreeSet::new();
    for directory in search_directories() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            let Some(name) = file_name.strip_prefix(PREFIX) else {
                continue;
            };
            if !valid_name(name) {
                continue;
            }
            let Ok(metadata) = std::fs::metadata(entry.path()) else {
                continue;
            };
            if metadata.is_file() && is_executable(&metadata) {
                names.insert(name.to_owned());
            }
        }
    }
    names.into_iter().collect()
}

fn run(name: &str, path: &Path, arguments: &[OsString]) -> ExitCode {
    match Command::new(path)
        .args(arguments)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
    {
        Ok(status) => exit_code(status),
        Err(error) => {
            output::note(format!(
                "helper `{}` at {} could not be started: {error}",
                program_name(name),
                path.display()
            ));
            ExitCode::from(ExitClass::Local.code())
        }
    }
}

fn exit_code(status: std::process::ExitStatus) -> ExitCode {
    if let Some(code) = status.code() {
        let code = u8::try_from(code).unwrap_or(ExitClass::Unexpected.code());
        ExitCode::from(code)
    } else if let Some(signal) = status.signal() {
        let code = 128u16.saturating_add(signal as u16);
        ExitCode::from(u8::try_from(code).unwrap_or(ExitClass::Unexpected.code()))
    } else {
        ExitCode::from(ExitClass::Unexpected.code())
    }
}

fn is_executable(metadata: &Metadata) -> bool {
    metadata.permissions().mode() & 0o111 != 0
}

/// The `PATH` directories to search, without empty entries or the current folder.
fn search_directories() -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    let current = std::env::current_dir()
        .ok()
        .map(|directory| directory.canonicalize().unwrap_or(directory));
    std::env::split_paths(&path)
        .filter(|entry| !entry.as_os_str().is_empty())
        .filter(|entry| !is_current_folder(entry, current.as_deref()))
        .collect()
}

fn is_current_folder(entry: &Path, current: Option<&Path>) -> bool {
    let Some(current) = current else {
        return false;
    };
    let resolved = if entry.is_absolute() {
        entry.to_path_buf()
    } else {
        current.join(entry)
    };
    match resolved.canonicalize() {
        Ok(path) => path == current,
        Err(_) => entry == Path::new(".") || entry == Path::new("./"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
}

impl FileIdentity {
    fn of(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_names_follow_the_closed_lowercase_shape() {
        for accepted in ["a", "hello", "hello-world", "a0-z9", "tool-"] {
            assert!(valid_name(accepted), "{accepted}");
        }
        for refused in [
            "",
            "Hello",
            "1hello",
            "-hello",
            "hello_world",
            "hello.world",
            "a/b",
            "..",
            "a b",
            "a\nb",
            "a\tb",
        ] {
            assert!(!valid_name(refused), "{refused:?}");
        }
    }
}
