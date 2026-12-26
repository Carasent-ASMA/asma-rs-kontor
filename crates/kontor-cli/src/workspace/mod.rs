//! `kontor workspace list|open|doctor`: VS Code workspace shortcuts driven by
//! the selected project configuration.

mod doctor;
mod jsonc;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::ArgMatches;
use clap_complete::engine::CompletionCandidate;

use crate::jira::config::read_project;
use crate::output::{self, ExitClass};
use crate::screen::SecretSet;
use crate::work_settings::workspaces_folder;

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some((name, sub)) = matches.subcommand() else {
        output::note("workspace needs a command, such as list");
        return ExitClass::Local;
    };
    let config_dir = sub.get_one::<String>("config_dir").map(String::as_str);
    let project = match read_project(config_dir) {
        Ok(project) => project,
        Err(problem) => {
            fail(&empty_secrets(), &problem);
            return ExitClass::Unexpected;
        }
    };
    let secrets = SecretSet::for_project(&project);
    let folder = match workspaces_folder(&project) {
        Ok(folder) => folder,
        Err(problem) => {
            fail(&secrets, &problem);
            return ExitClass::Unexpected;
        }
    };
    let Some(project_root) = sub
        .get_one::<String>("project_root")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    else {
        fail(&secrets, "workspace needs --project-root PATH");
        return ExitClass::Local;
    };
    let root = absolute_path(Path::new(project_root));
    if !root.is_dir() {
        fail(
            &secrets,
            "workspace project root does not exist or is not a directory",
        );
        return ExitClass::Local;
    }
    if workspace_folder_is_symlink(&root, &folder) {
        let workspace_dir = root.join(&folder);
        fail(
            &secrets,
            &format!(
                "Workspaces folder must not be a symbolic link: {}",
                workspace_dir.display()
            ),
        );
        return ExitClass::Code(2);
    }
    let workspace_dir = root.join(folder);
    match name {
        "list" => list(&workspace_dir, &secrets),
        "open" => {
            let Some(workspace_name) = sub.get_one::<String>("name") else {
                output::note(secrets.line("workspace open needs a NAME"));
                return ExitClass::Local;
            };
            open(&root, &workspace_dir, workspace_name, &secrets)
        }
        "doctor" => doctor::run(&workspace_dir, &secrets, sub.get_flag("fix")),
        other => {
            output::note(format!(
                "unknown workspace command: {}",
                secrets.line(other)
            ));
            ExitClass::Local
        }
    }
}

fn empty_secrets() -> SecretSet {
    SecretSet::for_project(&serde_yaml_ng::Mapping::new())
}

fn workspace_folder_is_symlink(root: &Path, folder: &str) -> bool {
    let mut current = root.to_path_buf();
    for component in Path::new(folder).components() {
        current.push(component.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    false
}

fn fail(secrets: &SecretSet, message: &str) {
    let _ = writeln!(std::io::stderr(), "❌ {}", secrets.line(message));
}

pub(super) fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

pub(super) fn workspace_files(workspace_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(workspace_dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".code-workspace"))
        })
        .collect();
    files.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    files
}

fn list(workspace_dir: &Path, secrets: &SecretSet) -> ExitClass {
    if !workspace_dir.is_dir() {
        println!("⚠ {}", secrets.line("No workspaces directory found"));
        return ExitClass::Attention;
    }
    let files = workspace_files(workspace_dir);
    if files.is_empty() {
        println!("⚠ {}", secrets.line("No .code-workspace files found"));
        return ExitClass::Attention;
    }
    println!(
        "ℹ {}",
        secrets.line(&format!(
            "Workspace directory: {}",
            workspace_dir.to_string_lossy()
        ))
    );
    for file in files {
        let stem = file
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        println!("📄 {}", secrets.line(&stem));
    }
    ExitClass::Success
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
}

fn open(root: &Path, workspace_dir: &Path, name: &str, secrets: &SecretSet) -> ExitClass {
    if !valid_name(name) {
        fail(secrets, &format!("Invalid workspace name: {name}"));
        return ExitClass::Unexpected;
    }
    let Some(workspace_file) = resolve_workspace_file(root, workspace_dir, name) else {
        fail(secrets, &format!("Workspace not found: {name}"));
        println!("ℹ {}", secrets.line("Hint: run `kontor workspace list`"));
        return ExitClass::Unexpected;
    };
    let file_name = workspace_file
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut command = Command::new("code");
    command.arg(&workspace_file);
    secrets.scrub_command(&mut command);
    match command.status() {
        Ok(status) if status.success() => {
            println!(
                "✅ {}",
                secrets.line(&format!("Opened workspace: {file_name}"))
            );
            ExitClass::Success
        }
        Ok(status) => {
            fail(secrets, &format!("Failed to open workspace: {file_name}"));
            match status.code() {
                Some(code) if (0..=255).contains(&code) => ExitClass::Code(code as u8),
                _ => ExitClass::Unexpected,
            }
        }
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => {
            fail(secrets, "VS Code 'code' command is not available in PATH");
            println!(
                "ℹ {}",
                secrets.line(
                    "Hint: VS Code -> Command Palette -> 'Shell Command: Install code command in PATH'"
                )
            );
            ExitClass::Unexpected
        }
        Err(_) => {
            fail(secrets, &format!("Failed to open workspace: {file_name}"));
            ExitClass::Unexpected
        }
    }
}

fn resolve_workspace_file(root: &Path, workspace_dir: &Path, name: &str) -> Option<PathBuf> {
    if !workspace_dir.is_dir() {
        return None;
    }
    let canonical_dir = workspace_dir.canonicalize().ok()?;
    let canonical_root = root.canonicalize().ok()?;
    if !canonical_dir.starts_with(&canonical_root) {
        return None;
    }
    let mut candidates = vec![name.to_owned()];
    if !name.ends_with(".code-workspace") {
        candidates.push(format!("{name}.code-workspace"));
    }
    for candidate in candidates {
        let path = workspace_dir.join(&candidate);
        let Ok(canonical) = path.canonicalize() else {
            continue;
        };
        if !canonical.starts_with(&canonical_dir) || !canonical.is_file() {
            continue;
        }
        return Some(path);
    }
    None
}

pub(crate) fn open_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let Some(config_dir) = crate::jira::captured_config_dir() else {
        return Vec::new();
    };
    let Some(project_root) = crate::jira::captured_project_root() else {
        return Vec::new();
    };
    let Ok(project) = read_project(Some(&config_dir)) else {
        return Vec::new();
    };
    let Ok(folder) = workspaces_folder(&project) else {
        return Vec::new();
    };
    let secrets = SecretSet::for_project(&project);
    let root = absolute_path(Path::new(project_root.trim()));
    if workspace_folder_is_symlink(&root, &folder) {
        return Vec::new();
    }
    let workspace_dir = root.join(folder);
    let lowered = crate::jira::client::casefold(current);
    let names: BTreeSet<String> = workspace_files(&workspace_dir)
        .into_iter()
        .filter_map(|file| {
            file.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .collect();
    names
        .into_iter()
        .filter(|name| crate::jira::client::casefold(name).starts_with(&lowered))
        .map(|name| CompletionCandidate::new(secrets.line(&name)))
        .collect()
}
