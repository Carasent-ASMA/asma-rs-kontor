//! `kontor git prune-branches`: delete local branches whose remote branch is gone.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use clap::ArgMatches;

use crate::output::ExitClass;

use super::checkout::process::{self, say};
use super::prune_refs::{
    Branch, branch_merged, current_branch, gone_branches_after_fetch, gone_branches_from_server,
    remove_branch_config, worktree_branches,
};
use super::workspace::{self, Location, first_line};

const DEFAULT_REMOTE: &str = "origin";

struct Target {
    path: PathBuf,
    label: String,
    root_target: bool,
}

struct TargetSet {
    targets: Vec<Target>,
    missing: Vec<String>,
}

fn say_missing(missing: &[String]) {
    if !missing.is_empty() {
        say(format!(
            "Skipped, folder is missing: {}",
            missing.join(", ")
        ));
    }
}

fn resolve_targets(
    workspace: &workspace::Workspace,
    scope: Option<&str>,
) -> Result<TargetSet, ExitClass> {
    if scope.is_none()
        || scope.is_some_and(|value| workspace::is_root_scope(value, &workspace.root_alias))
    {
        return Ok(TargetSet {
            targets: vec![Target {
                path: workspace.root.clone(),
                label: workspace.root_alias.clone(),
                root_target: true,
            }],
            missing: Vec::new(),
        });
    }
    let value = scope.unwrap_or_default();
    let entries = match workspace::load_modules(workspace) {
        Ok(entries) => entries,
        Err(problem) => {
            process::error(problem);
            return Err(ExitClass::Unexpected);
        }
    };
    let registry = workspace::load_registry(workspace);
    let selected = workspace::resolve_scope(value, &entries, registry.as_ref());
    if selected.is_empty() {
        process::error(format!("Scope not found: {value}"));
        return Err(ExitClass::Unexpected);
    }
    let mut targets = Vec::new();
    let mut missing = Vec::new();
    for entry in selected {
        if entry.path == "." {
            targets.push(Target {
                path: workspace.root.clone(),
                label: workspace.root_alias.clone(),
                root_target: true,
            });
            continue;
        }
        let path = workspace.root.join(&entry.path);
        if path.exists() {
            targets.push(Target {
                path,
                label: entry.path,
                root_target: false,
            });
        } else {
            missing.push(entry.path);
        }
    }
    if targets.is_empty() {
        say(format!("No repositories found for scope: {value}"));
        say_missing(&missing);
        return Err(ExitClass::Unexpected);
    }
    Ok(TargetSet { targets, missing })
}

fn verify_target(workspace: &workspace::Workspace, target: &Target) -> Result<PathBuf, String> {
    if target.root_target {
        return Ok(target.path.clone());
    }
    let checked = workspace::checked_module_path(&workspace.root, &target.label)?;
    if !matches!(workspace::classify_module(&checked), Location::OwnedSelf) {
        return Err("not a standalone git checkout".to_owned());
    }
    Ok(checked)
}

fn run(options: &Options) -> ExitClass {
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
    let Some(base_branch) = workspace.settings.base_branch.clone() else {
        process::error("project.forge.base_branch is missing");
        return ExitClass::Local;
    };
    if let Err(problem) = workspace::validate_remote(&options.remote) {
        process::error(problem);
        return ExitClass::Local;
    }
    let cwd = std::env::current_dir()
        .and_then(|path| path.canonicalize())
        .unwrap_or_else(|_| workspace.root.clone());
    let scope = options.repo.clone().or_else(|| {
        let entries = workspace::load_modules(&workspace).unwrap_or_default();
        workspace::infer_scope(&workspace, &entries, &cwd)
    });
    let TargetSet { targets, missing } = match resolve_targets(&workspace, scope.as_deref()) {
        Ok(set) => set,
        Err(class) => return class,
    };
    let mut protected = BTreeSet::new();
    protected.insert(base_branch);
    protected.insert("master".to_owned());
    protected.insert("main".to_owned());
    let mut removed = 0usize;
    let mut failures = 0usize;
    for target in &targets {
        let path = match verify_target(&workspace, target) {
            Ok(path) => path,
            Err(problem) => {
                process::error(format!("Failed for {}: {problem}", target.label));
                say_missing(&missing);
                return ExitClass::Unexpected;
            }
        };
        if options.dry_run {
            let branches = match gone_branches_from_server(&path, &options.remote) {
                Ok(branches) => branches,
                Err((code, detail)) => {
                    process::error(format!(
                        "Failed to fetch/prune remote '{}' in {}",
                        options.remote, target.label
                    ));
                    if !detail.is_empty() {
                        say(detail);
                    }
                    say_missing(&missing);
                    return ExitClass::Code(u8::try_from(code.clamp(1, 255)).unwrap_or(1));
                }
            };
            handle_branches(
                &path,
                &target.label,
                branches,
                &protected,
                options.force,
                true,
                &mut removed,
                &mut failures,
            );
            continue;
        }
        let fetched =
            process::network_git(&path, &["fetch", options.remote.as_str(), "--prune"], false);
        if fetched.interrupted || process::interrupted() {
            process::error("Prune interrupted");
            say_missing(&missing);
            return ExitClass::Code(130);
        }
        if !fetched.success() {
            process::error(format!(
                "Failed to fetch/prune remote '{}' in {}",
                options.remote, target.label
            ));
            let detail = first_line(&fetched.stderr);
            if !detail.is_empty() {
                say(detail);
            }
            let code = if fetched.code <= 0 { 1 } else { fetched.code };
            say_missing(&missing);
            return ExitClass::Code(u8::try_from(code.clamp(1, 255)).unwrap_or(1));
        }
        let branches = match gone_branches_after_fetch(&path) {
            Ok(branches) => branches,
            Err((code, detail)) => {
                process::error("Failed to list local branches");
                if !detail.is_empty() {
                    say(detail);
                }
                say_missing(&missing);
                return ExitClass::Code(u8::try_from(code.clamp(1, 255)).unwrap_or(1));
            }
        };
        handle_branches(
            &path,
            &target.label,
            branches,
            &protected,
            options.force,
            false,
            &mut removed,
            &mut failures,
        );
    }
    if options.dry_run {
        if failures > 0 {
            say(format!("Dry run failed: {failures} error(s)"));
            say_missing(&missing);
            return ExitClass::Unexpected;
        }
        say("Dry run complete");
        say_missing(&missing);
        return ExitClass::Success;
    }
    if failures > 0 {
        say(format!("Deleted {removed} branch(es), {failures} failed"));
        say_missing(&missing);
        return ExitClass::Unexpected;
    }
    say(format!(
        "Deleted {removed} local branch(es) with gone upstream"
    ));
    say_missing(&missing);
    ExitClass::Success
}

#[allow(clippy::too_many_arguments)]
fn handle_branches(
    path: &Path,
    label: &str,
    branches: Vec<Branch>,
    protected: &BTreeSet<String>,
    force: bool,
    dry_run: bool,
    removed: &mut usize,
    failures: &mut usize,
) {
    let current = current_branch(path);
    let in_worktree = match worktree_branches(path) {
        Ok(branches) => branches,
        Err(detail) => {
            *failures += 1;
            say(format!("{label}: failed to list worktrees: {detail}"));
            return;
        }
    };
    let mut deletable = Vec::new();
    let mut skipped = Vec::new();
    for branch in branches {
        if branch.name == current {
            skipped.push(format!("{} (current branch)", branch.name));
        } else if protected.contains(&branch.name) {
            skipped.push(format!("{} (protected)", branch.name));
        } else if in_worktree.contains(&branch.name) {
            skipped.push(format!("{} (worktree)", branch.name));
        } else {
            deletable.push(branch);
        }
    }
    if deletable.is_empty() && skipped.is_empty() {
        say(format!("{label}: no local branches with gone upstream"));
        return;
    }
    for entry in skipped {
        say(format!("{label}: skipping {entry}"));
    }
    let delete_flag = if force { "-D" } else { "-d" };
    for branch in deletable {
        let command = format!(
            "git -C {} branch {delete_flag} {}",
            path.display(),
            branch.name
        );
        say(command);
        if dry_run {
            continue;
        }
        let now_current = current_branch(path);
        let now_worktrees = match worktree_branches(path) {
            Ok(branches) => branches,
            Err(detail) => {
                *failures += 1;
                say(format!(
                    "{label}: failed to delete {}: {detail}",
                    branch.name
                ));
                return;
            }
        };
        if branch.name == now_current {
            say(format!(
                "{label}: skipping {} (current branch)",
                branch.name
            ));
            continue;
        }
        if now_worktrees.contains(&branch.name) {
            say(format!("{label}: skipping {} (worktree)", branch.name));
            continue;
        }
        let refname = format!("refs/heads/{}", branch.name);
        let still = process::read_git(path, &["rev-parse", "--verify", &refname], false);
        if !still.success() || still.stdout.trim() != branch.sha {
            say(format!(
                "{label}: skipping {} (branch changed)",
                branch.name
            ));
            continue;
        }
        if !force {
            match branch_merged(path, &branch) {
                Ok(true) => {}
                Ok(false) => {
                    *failures += 1;
                    say(format!(
                        "{label}: failed to delete {}: error: the branch '{}' is not fully merged",
                        branch.name, branch.name
                    ));
                    continue;
                }
                Err(detail) => {
                    *failures += 1;
                    say(format!(
                        "{label}: failed to delete {}: {detail}",
                        branch.name
                    ));
                    continue;
                }
            }
        }
        let deleted = process::write_git(
            path,
            &["update-ref", "--no-deref", "-d", &refname, &branch.sha],
            false,
        );
        if !deleted.success() {
            let current_ref = process::read_git(path, &["rev-parse", "--verify", &refname], false);
            if !current_ref.success() || current_ref.stdout.trim() != branch.sha {
                say(format!(
                    "{label}: skipping {} (branch changed)",
                    branch.name
                ));
                continue;
            }
            *failures += 1;
            let output = if !deleted.stderr.trim().is_empty() {
                deleted.stderr
            } else {
                deleted.stdout
            };
            let detail = first_line(&output);
            if detail.is_empty() {
                say(format!("{label}: failed to delete {}", branch.name));
            } else {
                say(format!(
                    "{label}: failed to delete {}: {detail}",
                    branch.name
                ));
            }
            continue;
        }
        let after_worktrees = match worktree_branches(path) {
            Ok(branches) => branches,
            Err(detail) => {
                *failures += 1;
                let restored =
                    process::write_git(path, &["update-ref", &refname, &branch.sha], false);
                if restored.success() {
                    say(format!(
                        "{label}: failed to delete {}: {detail} (branch restored)",
                        branch.name
                    ));
                } else {
                    say(format!(
                        "{label}: failed to restore {} after worktree list failed: {detail}",
                        branch.name
                    ));
                }
                return;
            }
        };
        if after_worktrees.contains(&branch.name) {
            let restored = process::write_git(path, &["update-ref", &refname, &branch.sha], false);
            if restored.success() {
                say(format!("{label}: skipping {} (worktree)", branch.name));
            } else {
                *failures += 1;
                say(format!(
                    "{label}: failed to restore {} after a worktree started using it",
                    branch.name
                ));
            }
            continue;
        }
        remove_branch_config(path, &branch.name);
        *removed += 1;
        say(format!("git branch {} {}", branch.name, branch.sha));
    }
}

struct Options {
    remote: String,
    force: bool,
    dry_run: bool,
    config_dir: Option<String>,
    project_root: Option<String>,
    repo: Option<String>,
}

pub(crate) fn run_command(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    let options = Options {
        remote: workspace::option(matches, "remote").unwrap_or_else(|| DEFAULT_REMOTE.to_owned()),
        force: matches.get_flag("force"),
        dry_run: matches.get_flag("dry_run"),
        config_dir: workspace::option(matches, "config_dir"),
        project_root: workspace::option(matches, "project_root"),
        repo: workspace::repo_option(git_matches, matches),
    };
    run(&options)
}
