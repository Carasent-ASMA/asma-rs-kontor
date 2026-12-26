//! `kontor git pull`: fast-forward only across named workspace repositories.

use std::path::{Path, PathBuf};

use clap::ArgMatches;

use crate::output::ExitClass;

use super::catalog::RepoEntry;
use super::checkout::process::{self, say};
use super::workspace::{self, Location, Workspace, combined_output};

const DEFAULT_JOBS: u64 = 40;
const MISSING_TRACKING: &[&str] = &[
    "there is no tracking information for the current branch",
    "no upstream configured for branch",
    "has no upstream branch",
];

struct PullOptions {
    jobs: u64,
    dry_run: bool,
    config_dir: Option<String>,
    project_root: Option<String>,
    repo: Option<String>,
}

enum Outcome {
    Success {
        label: String,
        missing_tracking: Option<String>,
    },
    Conflict {
        label: String,
        paths: Vec<String>,
    },
    Failure {
        label: String,
        lines: Vec<String>,
        code: i32,
    },
    Interrupted {
        label: String,
    },
}

fn label_of(label: &str) -> String {
    label.to_owned()
}

fn conflict_paths(path: &Path) -> Vec<String> {
    let result = process::read_git(path, &["diff", "--name-only", "--diff-filter=U"], false);
    if !result.success() {
        return Vec::new();
    }
    result
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn missing_tracking(output: &str) -> bool {
    let lowered = output.trim().to_lowercase();
    !lowered.is_empty()
        && MISSING_TRACKING
            .iter()
            .any(|marker| lowered.contains(marker))
}

fn failure_lines(output: &str) -> Vec<String> {
    let lines: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let named = lines
        .iter()
        .find(|line| line.contains("refs/heads/"))
        .cloned();
    let reason = lines
        .iter()
        .find(|line| {
            let lowered = line.to_lowercase();
            lowered.contains("no such ref was fetched")
                || lowered.contains("couldn't find remote ref")
        })
        .cloned();
    let selected: Vec<String> = [named, reason].into_iter().flatten().collect();
    if !selected.is_empty() {
        return selected;
    }
    lines.into_iter().take(1).collect()
}

fn run_one(
    workspace: &Workspace,
    entry: &RepoEntry,
    label: &str,
    dry_run: bool,
    parallel: bool,
) -> Outcome {
    let path: PathBuf = match workspace::checked_module_path(&workspace.root, &entry.path) {
        Ok(path) => path,
        Err(_) => {
            return Outcome::Failure {
                label: label_of(label),
                lines: vec!["not a standalone git checkout".to_owned()],
                code: 1,
            };
        }
    };
    if !matches!(workspace::classify_module(&path), Location::OwnedSelf) {
        return Outcome::Failure {
            label: label_of(label),
            lines: vec!["not a standalone git checkout".to_owned()],
            code: 1,
        };
    }
    let before = conflict_paths(&path);
    if !before.is_empty() {
        return Outcome::Conflict {
            label: label_of(label),
            paths: before,
        };
    }
    if !parallel {
        say(process::display_command(&path, &["pull", "--ff-only"]));
    }
    if dry_run {
        return Outcome::Success {
            label: label_of(label),
            missing_tracking: None,
        };
    }
    let pulled = process::network_git(&path, &["pull", "--ff-only"], false);
    if pulled.interrupted || process::interrupted() || pulled.code == 130 {
        return Outcome::Interrupted {
            label: label_of(label),
        };
    }
    if pulled.success() {
        return Outcome::Success {
            label: label_of(label),
            missing_tracking: None,
        };
    }
    let after = conflict_paths(&path);
    if !after.is_empty() {
        return Outcome::Conflict {
            label: label_of(label),
            paths: after,
        };
    }
    let output = combined_output(&pulled);
    if missing_tracking(&output) {
        let first = failure_lines(&output).into_iter().next();
        return Outcome::Success {
            label: label_of(label),
            missing_tracking: first,
        };
    }
    let code = if pulled.code <= 0 { 1 } else { pulled.code };
    Outcome::Failure {
        label: label_of(label),
        lines: failure_lines(&output),
        code,
    }
}

fn report(outcome: &Outcome, dry_run: bool) -> Option<i32> {
    match outcome {
        Outcome::Success {
            label,
            missing_tracking,
        } => {
            if dry_run {
                return None;
            }
            if let Some(detail) = missing_tracking {
                say(format!(
                    "{label}: skipping pull (current branch has no upstream tracking)"
                ));
                say(format!("  {detail}"));
            } else {
                say(format!("ok {label}"));
            }
            None
        }
        Outcome::Conflict { label, paths } => {
            process::error(format!(
                "Cannot pull for {label}: repository already has merge conflicts"
            ));
            for path in paths.iter().take(8) {
                say(format!("Conflict: {path}"));
            }
            say("Fix conflicts first, then retry with --pull");
            Some(1)
        }
        Outcome::Failure { label, lines, code } => {
            process::error(format!("{label}: pull failed"));
            for line in lines {
                say(format!("  {line}"));
            }
            Some(*code)
        }
        Outcome::Interrupted { label } => {
            process::error(format!("{label}: pull interrupted"));
            Some(130)
        }
    }
}

fn run_parallel(
    workspace: &Workspace,
    entries: &[RepoEntry],
    jobs: u64,
    dry_run: bool,
    parallel: bool,
) -> Vec<Outcome> {
    let effective_parallel = parallel && entries.len() > 1;
    let outcomes = workspace::parallel_map(entries, jobs, |_, entry| {
        run_one(
            workspace,
            entry,
            entry.repo_name(),
            dry_run,
            effective_parallel,
        )
    });
    outcomes
        .into_iter()
        .zip(entries.iter())
        .map(|(outcome, entry)| {
            outcome.unwrap_or_else(|| Outcome::Interrupted {
                label: label_of(entry.repo_name()),
            })
        })
        .collect()
}

fn execute(options: PullOptions, with_dependents: bool) -> ExitClass {
    if with_dependents {
        process::error(
            "Use --repo <name> (or --repo all) to choose repositories instead of --with-dependents.",
        );
        return ExitClass::Local;
    }
    process::install_interrupt_handler();
    let workspace = match workspace::load_workspace(
        options.config_dir.as_deref(),
        options.project_root.as_deref(),
        super::WorkspaceChange::Change(options.repo.as_deref()),
    ) {
        Ok(workspace) => workspace,
        Err(problem) => {
            process::error(problem);
            return ExitClass::Local;
        }
    };
    let entries = match workspace::load_modules(&workspace) {
        Ok(entries) => entries,
        Err(problem) => {
            process::error(problem);
            return ExitClass::Local;
        }
    };
    let cwd = std::env::current_dir()
        .and_then(|path| path.canonicalize())
        .unwrap_or_else(|_| workspace.root.clone());
    let scope = options
        .repo
        .clone()
        .or_else(|| workspace::infer_scope(&workspace, &entries, &cwd));
    let effective = scope.unwrap_or_else(|| workspace.root_alias.clone());
    if workspace::is_root_scope(&effective, &workspace.root_alias) {
        say(format!(
            "{} root already synced; no additional pull targets selected",
            workspace.root_alias
        ));
        return ExitClass::Success;
    }
    let registry = workspace::load_registry(&workspace);
    let selected: Vec<RepoEntry> = if matches!(effective.as_str(), "all" | "*") {
        entries
            .iter()
            .filter(|entry| entry.path != ".")
            .cloned()
            .collect()
    } else {
        let resolved = workspace::resolve_scope(&effective, &entries, registry.as_ref());
        if resolved.is_empty() {
            process::error(format!("Scope not found: {effective}"));
            return ExitClass::Unexpected;
        }
        resolved
            .into_iter()
            .filter(|entry| entry.path != ".")
            .collect()
    };
    if selected.is_empty() {
        say(format!(
            "{} root already synced; no additional pull targets selected",
            workspace.root_alias
        ));
        return ExitClass::Success;
    }
    let labels: Vec<&str> = selected.iter().map(RepoEntry::repo_name).collect();
    let noun = if labels.len() == 1 {
        "repository"
    } else {
        "repositories"
    };
    say(format!(
        "Pulling {} {noun}: {}",
        labels.len(),
        labels.join(", ")
    ));
    let parallel = selected.len() > 1;
    let outcomes = run_parallel(
        &workspace,
        &selected,
        options.jobs,
        options.dry_run,
        parallel,
    );
    let mut first_failure: Option<i32> = None;
    for outcome in &outcomes {
        if let Some(code) = report(outcome, options.dry_run)
            && first_failure.is_none()
        {
            first_failure = Some(code);
        }
    }
    if let Some(code) = first_failure {
        let clamped = if code <= 0 {
            1
        } else {
            u8::try_from(code).unwrap_or(1)
        };
        return ExitClass::Code(clamped);
    }
    if selected.len() == 1 {
        say(format!("Pull complete for {}", selected[0].repo_name()));
    } else {
        say(format!("Pull complete for {} repositories", selected.len()));
    }
    ExitClass::Success
}

pub(crate) fn run(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    let options = PullOptions {
        jobs: matches
            .get_one::<u64>("jobs")
            .copied()
            .unwrap_or(DEFAULT_JOBS),
        dry_run: matches.get_flag("dry_run"),
        config_dir: workspace::option(matches, "config_dir"),
        project_root: workspace::option(matches, "project_root"),
        repo: workspace::repo_option(git_matches, matches),
    };
    let with_dependents = matches.get_flag("with_dependents");
    let _ = matches.get_flag("target_only");
    execute(options, with_dependents)
}
