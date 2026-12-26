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
            fail(&problem);
            return ExitClass::Unexpected;
        }
    };
    let folder = match workspaces_folder(&project) {
        Ok(folder) => folder,
        Err(problem) => {
            fail(&problem);
            return ExitClass::Unexpected;
        }
    };
    let Some(project_root) = sub
        .get_one::<String>("project_root")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    else {
        fail("workspace needs --project-root PATH");
        return ExitClass::Local;
    };
    let root = absolute_path(Path::new(project_root));
    if !root.is_dir() {
        fail("workspace project root does not exist or is not a directory");
        return ExitClass::Local;
    }
    let workspace_dir = root.join(folder);
    let secrets = SecretSet::for_project(&project);
    match name {
        "list" => list(&workspace_dir, &secrets),
        "open" => {
            let Some(workspace_name) = sub.get_one::<String>("name") else {
                output::note("workspace open needs a NAME");
                return ExitClass::Local;
            };
            open(&root, &workspace_dir, workspace_name, &secrets)
        }
        "doctor" => doctor::run(&workspace_dir, &secrets, sub.get_flag("fix")),
        other => {
            output::note(format!("unknown workspace command: {other}"));
            ExitClass::Local
        }
    }
}

fn fail(message: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "❌ {}",
        crate::screen::safe_line(message)
    );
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
        fail(&format!("Invalid workspace name: {name}"));
        return ExitClass::Unexpected;
    }
    let Some(workspace_file) = resolve_workspace_file(root, workspace_dir, name) else {
        fail(&format!("Workspace not found: {name}"));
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
            fail(&format!("Failed to open workspace: {file_name}"));
            match status.code() {
                Some(code) if (0..=255).contains(&code) => ExitClass::Code(code as u8),
                _ => ExitClass::Unexpected,
            }
        }
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => {
            fail("VS Code 'code' command is not available in PATH");
            println!(
                "ℹ {}",
                secrets.line(
                    "Hint: VS Code -> Command Palette -> 'Shell Command: Install code command in PATH'"
                )
            );
            ExitClass::Unexpected
        }
        Err(_) => {
            fail(&format!("Failed to open workspace: {file_name}"));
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
    let workspace_dir = absolute_path(Path::new(project_root.trim())).join(folder);
    let lowered = current.to_ascii_lowercase();
    let names: BTreeSet<String> = workspace_files(&workspace_dir)
        .into_iter()
        .filter_map(|file| {
            file.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .collect();
    names
        .into_iter()
        .filter(|name| name.to_ascii_lowercase().starts_with(&lowered))
        .map(CompletionCandidate::new)
        .collect()
}
